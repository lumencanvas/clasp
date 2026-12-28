//! CAN buses with DBC signals, through a serial slcan adapter, one behind
//! a TCP serial server, or SocketCAN on Linux.

use super::{info, opt, OptionInfo, ProtocolInfo};

/// The CAN gateway, described.
pub(super) fn info_can() -> ProtocolInfo {
    info("can", "CAN bus", "serial", false, "/can", options())
}

fn options() -> Vec<OptionInfo> {
    vec![
        opt(
            "dbc",
            "file",
            "The bus's DBC file: its messages and signals. With no points listed, every signal is one",
        ),
        opt(
            "points",
            "points",
            "Signals to bring in, if not all: Message.Signal from the DBC file, or one written out (0x123 8|16@1- (0.1,0)), with access",
        ),
        opt(
            "writes",
            "flag",
            "Let writes go out as frames (off until turned on)",
        ),
        opt(
            "bitrate",
            "number",
            "The bus's bit rate, which an slcan adapter is set to (500000); SocketCAN's is set with ip link",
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
