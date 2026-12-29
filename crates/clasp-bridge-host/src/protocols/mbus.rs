//! Wired M-Bus meters, through a level converter on a serial port or an
//! M-Bus gateway on TCP.

use super::{info, opt, OptionInfo, ProtocolInfo};

/// The M-Bus gateway, described.
pub(super) fn info_mbus() -> ProtocolInfo {
    info("mbus", "M-Bus meters", "serial", false, "/mbus", options())
}

fn options() -> Vec<OptionInfo> {
    vec![
        opt(
            "points",
            "points",
            "The records to read: the meter (primary address 1 to 250, or the 8-digit number printed on it) and the record (5 energy, 12345678 volume storage 1), or status and meter",
        ),
        opt(
            "interval_ms",
            "number",
            "How often meters are read, in ms (60000)",
        ),
        opt(
            "groups",
            "json",
            "More poll groups, such as {\"hourly\": 3600000}",
        ),
        opt(
            "baud",
            "number",
            "The bus's speed: 300, 2400 (most meters) or 9600 (2400)",
        ),
        opt(
            "slack_ms",
            "number",
            "Time added to every wait for a reply, for converters and gateways that add delay (50; 300 over TCP)",
        ),
        opt(
            "retries",
            "number",
            "How many times a request without a valid reply is sent again (2)",
        ),
    ]
}
