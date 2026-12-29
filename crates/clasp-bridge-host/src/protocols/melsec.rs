//! Mitsubishi MELSEC PLCs over the MC protocol (SLMP).

use super::{choice, info, opt, OptionInfo, ProtocolInfo};

/// The MELSEC gateway, described.
pub(super) fn info_melsec() -> ProtocolInfo {
    info(
        "melsec",
        "Mitsubishi MELSEC",
        "device",
        false,
        "/melsec",
        options(),
    )
}

fn options() -> Vec<OptionInfo> {
    vec![
        opt(
            "points",
            "points",
            "The PLC's points: name, device (D100, M0, X1F, D100.F), type and more",
        ),
        choice(
            "series",
            &["q", "iqr", "iqf"],
            "The CPU: q for Q and L (and an iQ-R in Q mode), iqr, or iqf for an FX5, whose X and Y are octal (q)",
        ),
        choice(
            "code",
            &["binary", "ascii"],
            "The communication data code set for the port (binary)",
        ),
        choice("transport", &["tcp", "udp"], "As the port is opened (tcp)"),
        choice("frame", &["3e", "4e"], "The frame (3e)"),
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
        opt("network", "number", "Another station's network number (0)"),
        opt("station", "number", "Another station's number (255, this one)"),
        opt(
            "module_io",
            "text",
            "The module the request goes through (03FF, the CPU)",
        ),
        opt(
            "max_gap",
            "number",
            "Unread points allowed inside one read (0)",
        ),
        opt(
            "max_block",
            "number",
            "The most points one read takes (960 words, 7168 bits)",
        ),
    ]
}
