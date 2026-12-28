//! CANopen nodes on a CAN bus, through the CAN gateway's adapters, with
//! the gateway as the bus's SDO client.

use super::{info, opt, OptionInfo, ProtocolInfo};

/// The CANopen gateway, described.
pub(super) fn info_canopen() -> ProtocolInfo {
    info(
        "canopen",
        "CANopen nodes",
        "serial",
        false,
        "/canopen",
        options(),
    )
}

fn options() -> Vec<OptionInfo> {
    vec![
        opt(
            "points",
            "points",
            "Objects to read: the node (1 to 127) and the object's index in hex (5 6041, 5 6000.1), or with an EDS file its name; 5 state for the node's NMT state, 5 emcy for its emergencies",
        ),
        opt(
            "eds",
            "file",
            "The nodes' EDS file, for their objects' names and types (or an object of them by node: {\"5\": ...})",
        ),
        opt(
            "interval_ms",
            "number",
            "How often objects are read with SDO, in ms (1000); what a PDO carries comes as it is sent",
        ),
        opt(
            "groups",
            "json",
            "More poll groups, such as {\"slow\": 10000}",
        ),
        opt(
            "writes",
            "flag",
            "Let writes go out as SDO downloads and NMT commands (off until turned on)",
        ),
        opt(
            "start",
            "flag",
            "Put the nodes the points name in the operational state, at the start and when one boots; leave off when the bus has an NMT master (off)",
        ),
        opt(
            "sync_ms",
            "number",
            "Send SYNC this often, for nodes whose PDOs go on SYNC; leave off when something else sends it (off)",
        ),
        opt(
            "pdo",
            "flag",
            "Take objects a PDO carries from the PDO; off reads every object with SDO (on)",
        ),
        opt(
            "bitrate",
            "number",
            "The bus's bit rate, which an slcan adapter is set to (125000); SocketCAN's is set with ip link",
        ),
        opt(
            "sdo_timeout_ms",
            "number",
            "How long a node may take to answer an SDO request (500)",
        ),
        opt(
            "serial_baud",
            "number",
            "The serial port's speed, for adapters that are not USB (115200)",
        ),
        opt(
            "timeout_ms",
            "number",
            "How long to wait for the adapter (2000)",
        ),
    ]
}
