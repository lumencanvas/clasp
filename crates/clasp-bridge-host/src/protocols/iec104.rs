//! IEC 60870-5-104 telecontrol, as a controlling station.

use super::{info, opt, OptionInfo, ProtocolInfo};

/// The IEC 104 gateway, described.
pub(super) fn info_iec104() -> ProtocolInfo {
    info("iec104", "IEC 104", "device", false, "/iec104", options())
}

fn options() -> Vec<OptionInfo> {
    vec![
        opt(
            "points",
            "points",
            "The information objects: name, address ([station/]ioa, such as 4001 or 2/4001), access; a written point names its command (5001 single, 6001 float, sbo to select first)",
        ),
        opt(
            "writes",
            "flag",
            "Let commands reach the station (off until turned on)",
        ),
        opt(
            "common_address",
            "number",
            "The station's common address, for points that name none (1)",
        ),
        opt(
            "interrogate",
            "flag",
            "Ask each station for all its values once connected (on)",
        ),
        opt(
            "interrogation_s",
            "number",
            "Ask again this often, in seconds, besides what the station sends by itself (never)",
        ),
        opt(
            "counter_interrogation_s",
            "number",
            "Ask for counter readings this often, in seconds; they are read once connected (never again)",
        ),
        opt(
            "timeout_ms",
            "number",
            "How long to wait for the station to start data transfer (10000)",
        ),
    ]
}
