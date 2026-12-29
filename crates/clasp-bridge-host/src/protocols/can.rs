//! CAN buses with DBC signals, through a serial slcan adapter, one behind
//! a TCP serial server, or SocketCAN on Linux; and J1939 buses the same
//! ways.

use super::{info, opt, OptionInfo, ProtocolInfo};

/// The CAN gateway, described.
pub(super) fn info_can() -> ProtocolInfo {
    info("can", "CAN bus", "serial", false, "/can", options(false))
}

/// The J1939 gateway, described.
pub(super) fn info_j1939() -> ProtocolInfo {
    let mut options = options(true);
    options.push(opt(
        "address",
        "number",
        "The source address requests and writes go from (249, a service tool's); not claimed, so no node may use it",
    ));
    options.push(opt(
        "request_s",
        "number",
        "How often a point's request and DM2 are asked for again, in seconds (10)",
    ));
    info(
        "j1939",
        "J1939 vehicle bus",
        "serial",
        false,
        "/j1939",
        options,
    )
}

fn options(j1939: bool) -> Vec<OptionInfo> {
    vec![
        opt(
            "dbc",
            "file",
            if j1939 {
                "The bus's DBC file, such as a J1939 one. With no points listed, every signal is one, and DM1 too"
            } else {
                "The bus's DBC file: its messages and signals. With no points listed, every signal is one"
            },
        ),
        opt(
            "points",
            "points",
            if j1939 {
                "Signals to bring in, if not all: Message.Signal or a PGN written out (61444 24|16@1+ (0.125,0)), then from 0 for one node and request to ask for it; or DM1, DM2, VIN, nodes"
            } else {
                "Signals to bring in, if not all: Message.Signal from the DBC file, or one written out (0x123 8|16@1- (0.1,0)), with access"
            },
        ),
        opt(
            "writes",
            "flag",
            "Let writes go out as frames (off until turned on)",
        ),
        opt(
            "bitrate",
            "number",
            if j1939 {
                "The bus's bit rate, which an slcan adapter is set to (250000; 500000 for J1939-14); SocketCAN's is set with ip link"
            } else {
                "The bus's bit rate, which an slcan adapter is set to (500000); SocketCAN's is set with ip link"
            },
        ),
        opt(
            "listen_only",
            "flag",
            "Open an slcan adapter listening only: it sends nothing, not even acknowledgements (off)",
        ),
        opt(
            "stale_ms",
            "number",
            "A message not heard for this long makes its signals uncertain (three times its DBC cycle time; 0 never)",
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
