//! IEC 61850 IEDs over MMS, as a client.

use super::{choice, info, opt, OptionInfo, ProtocolInfo};

/// The IEC 61850 gateway, described.
pub(super) fn info_iec61850() -> ProtocolInfo {
    info(
        "iec61850",
        "IEC 61850",
        "device",
        false,
        "/iec61850",
        options(),
    )
}

fn options() -> Vec<OptionInfo> {
    vec![
        opt(
            "points",
            "points",
            "The IED's points: name and reference with its functional constraint (LD0/MMXU1.TotW.mag.f[MX]); a control is LD0/CSWI1.Pos[CO] with access write",
        ),
        opt(
            "scl",
            "file",
            "The IED's SCL file (ICD, IID, CID or SCD). With no points listed, its data sets' members and its controls are the points",
        ),
        opt(
            "ied",
            "text",
            "The IED to take from an SCL file of several, by name",
        ),
        opt(
            "reports",
            "list",
            "Report control blocks to enable, such as LD0/LLN0$BR$brcb01; the points their data sets carry come by report",
        ),
        opt(
            "interval_ms",
            "number",
            "How often the other points are read, in ms (1000)",
        ),
        opt(
            "groups",
            "json",
            "More poll groups, such as {\"fast\": 100}",
        ),
        opt(
            "writes",
            "flag",
            "Let setting writes and controls reach the IED (off until turned on)",
        ),
        opt(
            "originator",
            "text",
            "Who a control says it comes from, its orIdent (clasp)",
        ),
        choice(
            "origin",
            &[
                "remote",
                "station",
                "bay",
                "maintenance",
                "automatic-remote",
                "automatic-station",
                "automatic-bay",
            ],
            "Where a control says it comes from, which the IED checks against the bay's local or remote switch (remote)",
        ),
        opt(
            "timeout_ms",
            "number",
            "How long to wait for an answer (5000)",
        ),
    ]
}
