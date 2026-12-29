//! Omron PLCs over FINS.

use super::{choice, info, opt, OptionInfo, ProtocolInfo};

/// The FINS gateway, described.
pub(super) fn info_fins() -> ProtocolInfo {
    info("fins", "Omron FINS", "device", false, "/fins", options())
}

fn options() -> Vec<OptionInfo> {
    vec![
        opt(
            "points",
            "points",
            "The PLC's points: name, address (D100, W10.03, 0.01, E0_100, T5), type and more",
        ),
        choice("transport", &["udp", "tcp"], "FINS/UDP or FINS/TCP (udp)"),
        opt(
            "interval_ms",
            "number",
            "How often points are read, in ms (1000)",
        ),
        opt(
            "groups",
            "json",
            "More poll groups, such as {\"fast\": 100}",
        ),
        opt(
            "writes",
            "flag",
            "Let writes reach the PLC (off until turned on)",
        ),
        opt(
            "timeout_ms",
            "number",
            "How long to wait for an answer (3000)",
        ),
        opt(
            "node",
            "number",
            "The PLC's FINS node number (from its IP address, or told over TCP)",
        ),
        opt(
            "local_node",
            "number",
            "This computer's FINS node number (from its IP address, or given over TCP)",
        ),
        opt("network", "number", "The PLC's FINS network (0, this one)"),
        opt("unit", "number", "The unit in the PLC (0, the CPU)"),
        opt(
            "max_gap",
            "number",
            "Unread words allowed inside one read (0)",
        ),
        opt("max_block", "number", "The most words one read takes (999)"),
    ]
}
