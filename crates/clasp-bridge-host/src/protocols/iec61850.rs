//! IEC 61850 IEDs over MMS, as a client.

use super::{choice, info, opt, secret, OptionInfo, ProtocolInfo};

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
            "logs",
            "list",
            "Log control blocks to read, such as LD0/LLN0$LG$lcb01: each entry the IED logs comes as an event at _log/<block>, with its time, reason and values, those logged while the gateway was away when it is back",
        ),
        choice(
            "log_from",
            &["now", "oldest"],
            "Where a log is first read from: what is logged from now on, or the whole log (now)",
        ),
        opt(
            "files",
            "text",
            "A directory on the IED to watch, such as COMTRADE, or / for every file: each file that appears, a disturbance record among them, comes as an event at _files with its name, size and time",
        ),
        opt(
            "files_to",
            "text",
            "A directory on the machine running the bridge where new files from the IED are saved; none to only say them",
        ),
        choice(
            "files_from",
            &["now", "oldest"],
            "Which files are taken: those that appear from now on, or those already there too (now)",
        ),
        opt(
            "files_every_ms",
            "number",
            "How often the IED's directory is listed (10000)",
        ),
        opt(
            "max_file_mb",
            "number",
            "The largest file downloaded, in megabytes (64)",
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
        choice(
            "check",
            &["interlock", "synchrocheck", "both", "none"],
            "The checks a control asks the IED to make before it operates (interlock)",
        ),
        opt(
            "operate_timeout_ms",
            "number",
            "How long an operation under enhanced security may take to end, a motor driven switch's travel among it (30000)",
        ),
        opt(
            "setting_group",
            "number",
            "The setting group a write of a grouped setting (SG or SE) edits; the one in force unless given",
        ),
        opt(
            "timeout_ms",
            "number",
            "How long to wait for an answer (5000)",
        ),
        secret("password", "The IED's ACSE password, for an IED that asks for one"),
        opt(
            "psel",
            "text",
            "The IED's presentation selector, in hex (00000001), where it is not empty; an SCL file gives it",
        ),
        opt(
            "ssel",
            "text",
            "The IED's session selector, in hex (0001), where it is not empty",
        ),
        opt(
            "tsel",
            "text",
            "The IED's transport selector, in hex (0001 unless given)",
        ),
        opt(
            "ap_title",
            "text",
            "The IED's AP title, such as 1.1.1.999.1, for an IED that checks it",
        ),
        opt(
            "ae_qualifier",
            "number",
            "The IED's AE qualifier, such as 12, for an IED that checks it",
        ),
    ]
}

/// The GOOSE gateway, described.
pub(super) fn info_goose() -> ProtocolInfo {
    info(
        "iec61850-goose",
        "IEC 61850 GOOSE",
        "device",
        false,
        "/goose",
        vec![
            opt(
                "points",
                "points",
                "Members of a GOOSE data set: name and the control block with the member's place, LD0/LLN0$GO$gcbTrip[0], with q[1] after it for the member holding its quality",
            ),
            opt(
                "scl",
                "file",
                "The station's SCD, or an IED's ICD or CID. With no points listed, every GOOSE data set's members are the points, and each stream's address comes from it",
            ),
            opt(
                "ied",
                "text",
                "The one IED of the file whose GOOSE to take (every IED's)",
            ),
            opt(
                "streams",
                "json",
                "Each stream's address where no SCL file gives it: [{\"gocb\": \"LD0/LLN0$GO$gcbTrip\", \"mac\": \"01-0C-CD-01-00-01\", \"appid\": \"0001\", \"conf_rev\": 1}]; one not given is learned from its first frame",
            ),
            opt(
                "capture",
                "text",
                "A capture file (pcap) on the machine running the bridge, played in place of the interface at its recorded pace",
            ),
            opt(
                "simulation",
                "flag",
                "Take a test set's simulated GOOSE in place of the real stream, in doubt (off)",
            ),
            opt(
                "wait_ms",
                "number",
                "How long a stream may go unheard after starting before its points are bad (10000)",
            ),
            opt(
                "browse_ms",
                "number",
                "How long a look listens for streams (5000)",
            ),
        ],
    )
}
