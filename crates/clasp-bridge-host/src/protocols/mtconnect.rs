//! MTConnect machine tools, through their agent.

use super::{info, opt, OptionInfo, ProtocolInfo};

/// The MTConnect gateway, described.
pub(super) fn info_mtconnect() -> ProtocolInfo {
    info(
        "mtconnect",
        "MTConnect",
        "url",
        false,
        "/mtconnect",
        options(),
    )
}

fn options() -> Vec<OptionInfo> {
    vec![
        opt(
            "interval_ms",
            "number",
            "How often the agent is asked what changed, in ms (1000)",
        ),
        opt(
            "stream",
            "flag",
            "Have the agent send what changed as it changes, at most every interval, on one request (off)",
        ),
        opt(
            "devices",
            "json",
            "The devices brought in, by name, such as [\"VMC-3Axis\"] (all)",
        ),
        opt(
            "paths",
            "flag",
            "Put each data item under its components' names (off)",
        ),
        opt("agent", "flag", "Bring in the agent's own device too (off)"),
        opt(
            "count",
            "number",
            "The most observations one ask takes (1000)",
        ),
        opt(
            "timeout_ms",
            "number",
            "How long to wait for the agent (5000)",
        ),
    ]
}
