//! What a GOOSE bridge's options say: the interface the frames arrive on
//! (or a capture to play), what each stream is addressed to, and how a
//! test stream and a stream not yet heard are taken.

use iec61850_kit::MacAddr;
use serde::Deserialize;
use serde_json::Value as Json;
use std::path::PathBuf;
use std::time::Duration;

use super::member::control_block;

/// The options a GOOSE bridge reads.
pub const OPTIONS: &[&str] = &[
    "scl",
    "ied",
    "streams",
    "capture",
    "simulation",
    "wait_ms",
    "browse_ms",
];

/// What a stream's frames are addressed to, as its SCL file's
/// `Communication` says. Not given, it is learned from the first frame
/// carrying the control block's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stream {
    pub gocb: String,
    pub mac: Option<MacAddr>,
    pub appid: Option<u16>,
    /// The configuration revision the frames must carry.
    pub conf_rev: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The network interface, `eth0` or `en0`; none when a capture plays.
    pub interface: Option<String>,
    /// A capture file (classic pcap) played in place of an interface, at
    /// the pace it was recorded.
    pub capture: Option<PathBuf>,
    /// Take simulated (test) frames in place of the real ones, as an IED
    /// under test does.
    pub simulation: bool,
    /// How long a stream may go unheard after connecting before its
    /// points are bad.
    pub wait: Duration,
    /// How long a look listens.
    pub browse_for: Duration,
    pub streams: Vec<Stream>,
}

#[derive(Deserialize)]
struct Given {
    capture: Option<String>,
    simulation: Option<bool>,
    wait_ms: Option<u64>,
    browse_ms: Option<u64>,
    streams: Option<Vec<Json>>,
}

impl Settings {
    /// The settings for GOOSE arriving on the interface `addr`.
    pub fn from_options(addr: &str, options: &Json) -> Result<Settings, String> {
        let mine: serde_json::Map<_, _> = options
            .as_object()
            .map(|map| {
                map.iter()
                    .filter(|(k, _)| OPTIONS.contains(&k.as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let g: Given =
            serde_json::from_value(Json::Object(mine)).map_err(|e| format!("options: {e}"))?;
        let capture = g
            .capture
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            .map(PathBuf::from);
        let addr = addr.trim();
        let interface = match (&capture, addr) {
            (Some(_), _) => None,
            (None, "") => {
                return Err(
                    "give the network interface the GOOSE arrives on, such as eth0, \
                     or a capture file to play as capture"
                        .into(),
                )
            }
            (None, iface) if iface.contains(['/', ':', ' ']) => {
                return Err(format!(
                    "{iface:?} is not a network interface: give its name, such as eth0 or en0"
                ))
            }
            (None, iface) => Some(iface.to_string()),
        };
        let ms = |given: Option<u64>, default: u64, least: u64, most: u64| {
            Duration::from_millis(given.unwrap_or(default).clamp(least, most))
        };
        let streams = g
            .streams
            .unwrap_or_default()
            .iter()
            .map(stream)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Settings {
            interface,
            capture,
            simulation: g.simulation.unwrap_or(false),
            wait: ms(g.wait_ms, 10_000, 500, 600_000),
            browse_for: ms(g.browse_ms, 5_000, 500, 25_000),
            streams,
        })
    }

    /// What `gocb`'s frames are addressed to, when the options say.
    pub fn stream(&self, gocb: &str) -> Option<&Stream> {
        self.streams.iter().find(|s| s.gocb == gocb)
    }
}

/// `{"gocb": "BAY1LD0/LLN0$GO$gcbTrip", "mac": "01-0C-CD-01-00-01",
/// "appid": "0x0001", "conf_rev": 1}`; all but `gocb` may be left out.
fn stream(given: &Json) -> Result<Stream, String> {
    let wrong = |why: &str| format!("streams: {given}: {why}");
    let map = given.as_object().ok_or_else(|| {
        wrong("give each stream as {\"gocb\": ..., \"mac\": ..., \"appid\": ...}")
    })?;
    for key in map.keys() {
        if !["gocb", "mac", "appid", "conf_rev"].contains(&key.as_str()) {
            return Err(wrong(&format!(
                "{key} is not a stream's: gocb, mac, appid and conf_rev are"
            )));
        }
    }
    let gocb = map
        .get("gocb")
        .and_then(Json::as_str)
        .and_then(control_block)
        .ok_or_else(|| wrong("gocb names the control block, BAY1LD0/LLN0$GO$gcbTrip"))?;
    let mac = match map.get("mac") {
        None | Some(Json::Null) => None,
        Some(Json::String(text)) if text.trim().is_empty() => None,
        Some(Json::String(text)) => {
            let mac = MacAddr::parse(text.trim())
                .map_err(|_| wrong("mac is a MAC address, 01-0C-CD-01-00-01"))?;
            if !mac.is_goose_multicast() {
                return Err(wrong(
                    "mac is not a GOOSE address: they run from 01-0C-CD-01-00-00 to 01-0C-CD-01-01-FF",
                ));
            }
            Some(mac)
        }
        Some(_) => return Err(wrong("mac is text, 01-0C-CD-01-00-01")),
    };
    let appid = match map.get("appid") {
        None | Some(Json::Null) => None,
        Some(Json::Number(n)) => Some(
            n.as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .ok_or_else(|| wrong("appid is 0 to 0xFFFF"))?,
        ),
        Some(Json::String(text)) if text.trim().is_empty() => None,
        Some(Json::String(text)) => {
            let text = text.trim();
            let parsed = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
                Some(hex) => u16::from_str_radix(hex, 16).ok(),
                None => u16::from_str_radix(text, 16).ok(),
            };
            Some(parsed.ok_or_else(|| wrong("appid is hex, as SCL writes it: 0001 or 0x0001"))?)
        }
        Some(_) => return Err(wrong("appid is a number, or hex text")),
    };
    let conf_rev = match map.get("conf_rev") {
        None | Some(Json::Null) => None,
        Some(n) => Some(
            n.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| wrong("conf_rev is a whole number"))?,
        ),
    };
    if mac.is_some() != appid.is_some() {
        return Err(wrong(
            "give mac and appid together, or neither to learn them",
        ));
    }
    Ok(Stream {
        gocb,
        mac,
        appid,
        conf_rev,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_interface_or_a_capture_and_the_streams() {
        let s = Settings::from_options("eth0", &json!({})).unwrap();
        assert_eq!(s.interface.as_deref(), Some("eth0"));
        assert_eq!(s.wait, Duration::from_secs(10));
        assert!(!s.simulation);
        let s = Settings::from_options(
            "",
            &json!({"capture": "bay.pcap", "simulation": true, "wait_ms": 1,
                "streams": [
                    {"gocb": "BAY1LD0/LLN0.gcbTrip", "mac": "01-0C-CD-01-00-01", "appid": "0001", "conf_rev": 2},
                    {"gocb": "BAY2LD0/LLN0$GO$gcbMeas", "appid": null},
                ]}),
        )
        .unwrap();
        assert_eq!(s.interface, None);
        assert_eq!(s.capture, Some(PathBuf::from("bay.pcap")));
        assert_eq!(s.wait, Duration::from_millis(500));
        let trip = s.stream("BAY1LD0/LLN0$GO$gcbTrip").unwrap();
        assert_eq!(trip.appid, Some(1));
        assert_eq!(trip.conf_rev, Some(2));
        assert_eq!(
            trip.mac.map(|m| m.to_string()).as_deref(),
            Some("01-0C-CD-01-00-01")
        );
        assert_eq!(s.stream("BAY2LD0/LLN0$GO$gcbMeas").unwrap().mac, None);

        for (addr, options, says) in [
            ("", json!({}), "network interface"),
            ("10.0.0.5:102", json!({}), "not a network interface"),
            ("eth0", json!({"streams": [{"gocb": "nope"}]}), "gocb names"),
            (
                "eth0",
                json!({"streams": [{"gocb": "A/LLN0$GO$g", "mac": "01-00-5E-00-00-01", "appid": 1}]}),
                "not a GOOSE address",
            ),
            (
                "eth0",
                json!({"streams": [{"gocb": "A/LLN0$GO$g", "appid": 1}]}),
                "together",
            ),
            (
                "eth0",
                json!({"streams": [{"gocb": "A/LLN0$GO$g", "vlan": 1}]}),
                "not a stream's",
            ),
            (
                "eth0",
                json!({"streams": [{"gocb": "A/LLN0$GO$g", "mac": "01-0C-CD-01-00-01", "appid": 70000}]}),
                "0xFFFF",
            ),
        ] {
            let e = Settings::from_options(addr, &options).unwrap_err();
            assert!(e.contains(says), "{e}");
        }
    }
}
