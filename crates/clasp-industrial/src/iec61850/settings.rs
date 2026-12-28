//! What an IEC 61850 bridge's options say: where the IED is and how it is
//! addressed, which report control blocks to take, and how a control and
//! a setting are written.

use super::association::Addressing;
use iec61850_kit::client::{Check, OriginCategory};
use iec61850_kit::common::{Fc, ObjectReference};
use serde::Deserialize;
use std::time::Duration;

/// The options an IEC 61850 bridge reads.
pub const OPTIONS: &[&str] = &[
    "reports",
    "originator",
    "origin",
    "check",
    "operate_timeout_ms",
    "setting_group",
    "timeout_ms",
    "scl",
    "ied",
    "password",
    "tsel",
    "ssel",
    "psel",
    "ap_title",
    "ae_qualifier",
];

/// MMS over TCP.
pub const PORT: u16 = 102;

/// A report control block to enable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rcb {
    /// Its MMS name, `IED1LD0/LLN0$RP$urcb01`.
    pub reference: String,
    /// `BR` (buffered) or `RP` (unbuffered).
    pub fc: Fc,
}

/// An IED, as configured.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `host:port` (port 102 unless given).
    pub addr: String,
    /// The report control blocks to enable, whose data sets' points then
    /// come by report.
    pub reports: Vec<Rcb>,
    /// The `orIdent` of a control the gateway sends.
    pub originator: String,
    /// Its `orCat`: where it says the control comes from, which the IED
    /// checks against the bay's local or remote switch.
    pub origin: OriginCategory,
    /// The checks a control asks the IED to make: interlocking unless
    /// said, synchrocheck too, or neither.
    pub check: Check,
    /// How long an operation under enhanced security may take to end,
    /// a motor driven switch among them.
    pub operate_timeout: Duration,
    /// The setting group a write under SE edits: the one in force unless
    /// said.
    pub setting_group: Option<u32>,
    pub timeout: Duration,
    pub addressing: Addressing,
}

#[derive(Deserialize)]
struct Given {
    reports: Option<Vec<String>>,
    originator: Option<String>,
    origin: Option<String>,
    check: Option<String>,
    operate_timeout_ms: Option<u64>,
    setting_group: Option<u32>,
    timeout_ms: Option<u64>,
}

impl Rcb {
    /// `IED1LD0/LLN0$BR$brcb01`, or `IED1LD0/LLN0.brcb01[BR]`.
    pub fn parse(text: &str) -> Result<Rcb, String> {
        let text = text.trim();
        let wrong = || {
            format!(
                "report {text:?}: name a report control block as IED1LD0/LLN0$RP$urcb01, \
                 or IED1LD0/LLN0.urcb01[RP] (BR for a buffered one)"
            )
        };
        let (reference, fc) = match text.strip_suffix(']').and_then(|t| t.rsplit_once('[')) {
            Some((reference, fc)) => {
                let fc = Fc::parse(fc.trim()).ok_or_else(wrong)?;
                let parsed = ObjectReference::parse(reference.trim()).map_err(|_| wrong())?;
                if parsed.fc.is_some() {
                    return Err(wrong());
                }
                let (domain, item) = parsed.to_mms(fc);
                (format!("{domain}/{item}"), fc)
            }
            None => {
                let parsed = ObjectReference::parse(text).map_err(|_| wrong())?;
                (text.to_string(), parsed.fc.ok_or_else(wrong)?)
            }
        };
        if !matches!(fc, Fc::RP | Fc::BR) {
            return Err(wrong());
        }
        // The block itself, under its node: LD/LN$RP$name.
        if reference.split('$').count() != 3 {
            return Err(wrong());
        }
        Ok(Rcb { reference, fc })
    }

    pub fn buffered(&self) -> bool {
        self.fc == Fc::BR
    }
}

impl Settings {
    /// The settings for the IED at `addr`.
    pub fn from_options(addr: &str, options: &serde_json::Value) -> Result<Settings, String> {
        let mine: serde_json::Map<_, _> = options
            .as_object()
            .map(|map| {
                map.iter()
                    .filter(|(k, _)| OPTIONS.contains(&k.as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let g: Given = serde_json::from_value(serde_json::Value::Object(mine.clone()))
            .map_err(|e| format!("options: {e}"))?;
        let addr = addr.trim();
        if addr.is_empty() {
            return Err("give the IED's address".into());
        }
        let has_port = addr
            .rsplit_once(':')
            .is_some_and(|(_, port)| port.parse::<u16>().is_ok())
            && !addr.ends_with(']');
        let addr = if has_port {
            addr.to_string()
        } else {
            format!("{addr}:{PORT}")
        };
        let mut reports = Vec::new();
        for text in g.reports.unwrap_or_default() {
            let rcb = Rcb::parse(&text)?;
            if reports.contains(&rcb) {
                return Err(format!("report {} is given twice", rcb.reference));
            }
            reports.push(rcb);
        }
        let originator = g.originator.unwrap_or_else(|| "clasp".into());
        if originator.len() > 64 || !originator.is_ascii() {
            return Err("originator is at most 64 plain characters".into());
        }
        let origin = match g.origin.as_deref().map(str::trim) {
            None | Some("remote") => OriginCategory::RemoteControl,
            Some("station") => OriginCategory::StationControl,
            Some("bay") => OriginCategory::BayControl,
            Some("automatic-remote") => OriginCategory::AutomaticRemote,
            Some("automatic-station") => OriginCategory::AutomaticStation,
            Some("automatic-bay") => OriginCategory::AutomaticBay,
            Some("maintenance") => OriginCategory::Maintenance,
            Some(other) => {
                return Err(format!(
                    "origin {other:?} is remote, station, bay, automatic-remote, \
                     automatic-station, automatic-bay or maintenance"
                ))
            }
        };
        let check = match g.check.as_deref().map(str::trim) {
            None | Some("interlock") => Check {
                interlock: true,
                synchro: false,
            },
            Some("synchrocheck") => Check {
                interlock: false,
                synchro: true,
            },
            Some("both") => Check::BOTH,
            Some("none") => Check::NONE,
            Some(other) => {
                return Err(format!(
                    "check {other:?} is interlock, synchrocheck, both or none"
                ))
            }
        };
        if g.setting_group == Some(0) {
            return Err("setting_group counts from 1".into());
        }
        Ok(Settings {
            addr,
            reports,
            originator,
            origin,
            check,
            operate_timeout: Duration::from_millis(
                g.operate_timeout_ms.unwrap_or(30_000).clamp(1000, 600_000),
            ),
            setting_group: g.setting_group,
            timeout: Duration::from_millis(g.timeout_ms.unwrap_or(5000).clamp(200, 60_000)),
            addressing: Addressing::from_options(&serde_json::Value::Object(mine))?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn port_102_and_no_reports_unless_said() {
        let s = Settings::from_options("10.0.0.5", &json!({})).unwrap();
        assert_eq!(s.addr, "10.0.0.5:102");
        assert!(s.reports.is_empty());
        assert_eq!(s.originator, "clasp");
        assert_eq!(s.origin, OriginCategory::RemoteControl);
        assert_eq!(s.timeout, Duration::from_secs(5));
        assert_eq!((s.check.interlock, s.check.synchro), (true, false));
        assert_eq!(s.operate_timeout, Duration::from_secs(30));
        assert_eq!(s.setting_group, None);
        assert_eq!(s.addressing, Addressing::default());
        let s = Settings::from_options(
            "x",
            &json!({"check": "both", "operate_timeout_ms": 90000, "setting_group": 2, "psel": "00000001"}),
        )
        .unwrap();
        assert_eq!(s.check, Check::BOTH);
        assert_eq!(s.operate_timeout, Duration::from_secs(90));
        assert_eq!(s.setting_group, Some(2));
        assert_eq!(s.addressing.psel, Some(vec![0, 0, 0, 1]));
        let s = Settings::from_options(
            "relay.local:10102",
            &json!({
                "reports": ["IED1LD0/LLN0$BR$brcb01", "IED1LD0/LLN0.urcbA[RP]"],
                "originator": "scada-1",
                "origin": "station",
                "timeout_ms": 10,
            }),
        )
        .unwrap();
        assert_eq!(s.addr, "relay.local:10102");
        assert_eq!(
            s.reports,
            [
                Rcb {
                    reference: "IED1LD0/LLN0$BR$brcb01".into(),
                    fc: Fc::BR
                },
                Rcb {
                    reference: "IED1LD0/LLN0$RP$urcbA".into(),
                    fc: Fc::RP
                }
            ]
        );
        assert!(s.reports[0].buffered() && !s.reports[1].buffered());
        assert_eq!(s.originator, "scada-1");
        assert_eq!(s.origin, OriginCategory::StationControl);
        assert_eq!(s.timeout, Duration::from_millis(200));
    }

    #[test]
    fn a_report_is_a_control_block() {
        for bad in [
            "IED1LD0/LLN0.urcbA",
            "IED1LD0/LLN0$ST$Mod",
            "IED1LD0/LLN0$RP$urcbA$RptEna",
            "IED1LD0/LLN0.urcbA[MX]",
            "IED1LD0/LLN0$RP$urcbA[RP]",
            "urcbA",
        ] {
            let e = Settings::from_options("x", &json!({ "reports": [bad] })).unwrap_err();
            assert!(e.contains("report control block"), "{bad}: {e}");
        }
        let e = Settings::from_options("x", &json!({"reports": ["A/LLN0$RP$u", "A/LLN0.u[RP]"]}))
            .unwrap_err();
        assert!(e.contains("twice"), "{e}");
        assert!(Settings::from_options(" ", &json!({})).is_err());
        assert!(Settings::from_options("x", &json!({"originator": "é"})).is_err());
        assert!(Settings::from_options("x", &json!({"origin": "local"})).is_err());
        assert!(Settings::from_options("x", &json!({"check": "all"})).is_err());
        assert!(Settings::from_options("x", &json!({"setting_group": 0})).is_err());
        assert!(Settings::from_options("x", &json!({"tsel": "1"})).is_err());
    }
}
