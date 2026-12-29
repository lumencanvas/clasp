//! `clasp bridge`: run a protocol bridge against a CLASP router.
//!
//! The bridge is built by `clasp_bridge_host::create_bridge`, the same
//! factory the Bridge app's service and a relay use, so a protocol takes the
//! same options everywhere, and run by `clasp_bridge_host::forward`, as a
//! relay runs the bridges it hosts.

use anyhow::{bail, Result};
use clasp_bridge::BridgeSpec;
pub use clasp_bridge_host::{create_bridge, default_addr, forward};

/// Parse `key=value` options into a JSON object. A value that is a JSON
/// array, object, `true`, `false` or `null` is taken as JSON, and so is a
/// number written the way JSON writes it back (`7`, `0.5`, `-3`), and a JSON
/// string in double quotes is taken without its quotes. Anything else is the
/// text as given, so `password=007` or `password=1e3` stays a string. A
/// `password` or `token` is always the text as given: `password=123456` is
/// not a number.
///
/// A value starting with `@` is the contents of the file it names, read the
/// same way: `points=@points.json`, `points_csv=@points.csv`. `@@` starts a
/// value that is text beginning with `@`.
pub fn parse_options(opts: &[String]) -> Result<serde_json::Value> {
    let mut map = serde_json::Map::new();
    for opt in opts {
        let Some((key, value)) = opt.split_once('=') else {
            bail!("option '{}' is not key=value", opt);
        };
        let key = key.trim();
        if key.is_empty() {
            bail!("option '{}' has no key", opt);
        }
        let value = match value.strip_prefix('@') {
            Some(escaped) if escaped.starts_with('@') => {
                serde_json::Value::String(escaped.to_string())
            }
            Some(path) => {
                let text = std::fs::read_to_string(path)
                    .map_err(|e| anyhow::anyhow!("option {key}: reading {path}: {e}"))?;
                option_value(key, text.trim_end())
            }
            None => option_value(key, value),
        };
        map.insert(key.to_string(), value);
    }
    Ok(serde_json::Value::Object(map))
}

fn option_value(key: &str, text: &str) -> serde_json::Value {
    if matches!(key, "password" | "token") {
        return serde_json::Value::String(text.to_string());
    }
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Number(n)) if n.to_string() == text => serde_json::Value::Number(n),
        Ok(serde_json::Value::Number(_)) | Err(_) => serde_json::Value::String(text.to_string()),
        Ok(other) => other,
    }
}

/// Build the spec for `clasp bridge`. `options_json` is a JSON object of
/// options (from `CLASP_BRIDGE_OPTIONS`); `opts` override its keys.
pub fn spec(
    protocol: &str,
    addr: Option<String>,
    output: Option<String>,
    options_json: Option<&str>,
    opts: &[String],
) -> Result<BridgeSpec> {
    let mut options = match options_json.map(str::trim).filter(|s| !s.is_empty()) {
        Some(json) => match serde_json::from_str(json) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => bail!("CLASP_BRIDGE_OPTIONS must be a JSON object"),
        },
        None => serde_json::Map::new(),
    };
    if let serde_json::Value::Object(given) = parse_options(opts)? {
        options.extend(given);
    }
    let addr = match addr {
        Some(a) => a,
        None => match default_addr(protocol) {
            Some(a) => a.to_string(),
            None => bail!("the {} bridge needs --addr", protocol),
        },
    };
    let (target, target_addr) = match output {
        // OSC, MIDI and Art-Net send to an output of their own protocol.
        Some(out) => (protocol.to_string(), out),
        None => ("clasp".to_string(), "router".to_string()),
    };
    Ok(BridgeSpec {
        id: format!("cli-{}", std::process::id()),
        protocol: protocol.to_string(),
        addr,
        target,
        target_addr,
        options: Some(serde_json::Value::Object(options)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_json_or_strings() {
        let opts: Vec<String> = [
            "universe=3",
            "universes=[1,2]",
            "multicast=false",
            "interface=enttec-pro",
            "url=ws://host:1/a=b",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let parsed = parse_options(&opts).unwrap();
        assert_eq!(parsed["universe"], 3);
        assert_eq!(parsed["universes"], serde_json::json!([1, 2]));
        assert_eq!(parsed["multicast"], false);
        assert_eq!(parsed["interface"], "enttec-pro");
        assert_eq!(parsed["url"], "ws://host:1/a=b");
        assert!(parse_options(&["novalue".into()]).is_err());
        assert!(parse_options(&["=1".into()]).is_err());
    }

    /// A number only stays a number if JSON writes it back the same way, so
    /// a password or an id keeps its exact text.
    #[test]
    fn number_like_text_keeps_its_text() {
        let opts: Vec<String> = [
            "password=007",
            "pin=1e3",
            "ratio=1.50",
            "count=12",
            "level=-0.5",
            "name=\"42\"",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let parsed = parse_options(&opts).unwrap();
        assert_eq!(parsed["password"], "007");
        assert_eq!(parsed["pin"], "1e3");
        assert_eq!(parsed["ratio"], "1.50");
        assert_eq!(parsed["count"], 12);
        assert_eq!(parsed["level"], -0.5);
        assert_eq!(parsed["name"], "42");
    }

    #[test]
    fn a_spec_uses_the_protocol_default_address_or_asks_for_one() {
        let s = spec("osc", None, None, None, &[]).unwrap();
        assert_eq!(s.addr, "0.0.0.0:9000");
        assert_eq!(s.target, "clasp");
        let s = spec("osc", None, Some("10.0.0.2:8000".into()), None, &[]).unwrap();
        assert_eq!(
            (s.target.as_str(), s.target_addr.as_str()),
            ("osc", "10.0.0.2:8000")
        );
        assert!(spec("dmx", None, None, None, &[]).is_err());
        let s = spec(
            "dmx",
            Some("/dev/ttyUSB0".into()),
            None,
            None,
            &["universe=1".into()],
        )
        .unwrap();
        assert_eq!(s.options.unwrap()["universe"], 1);
    }

    #[test]
    fn options_json_is_overridden_by_dash_o() {
        let json = r#"{"universe": 2, "interface": "open-dmx"}"#;
        let s = spec(
            "dmx",
            Some("p".into()),
            None,
            Some(json),
            &["universe=5".into()],
        )
        .unwrap();
        let options = s.options.unwrap();
        assert_eq!(options["universe"], 5);
        assert_eq!(options["interface"], "open-dmx");
        assert!(spec("dmx", Some("p".into()), None, Some("[1]"), &[]).is_err());
        assert!(spec("osc", None, None, Some("  "), &[]).is_ok());
    }
}

#[cfg(test)]
mod file_tests {
    use super::*;

    #[test]
    fn an_option_reads_a_file_named_with_at() {
        let dir = std::env::temp_dir().join(format!("clasp-cli-opt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let json = dir.join("points.json");
        let csv = dir.join("points.csv");
        std::fs::write(&json, r#"[{"name": "a", "source": "40001"}]"#).unwrap();
        std::fs::write(&csv, "name,source\na,40001\n").unwrap();
        let options = parse_options(&[
            format!("points=@{}", json.display()),
            format!("points_csv=@{}", csv.display()),
            "label=@@home".to_string(),
        ])
        .unwrap();
        assert_eq!(options["points"][0]["source"], "40001");
        assert_eq!(options["points_csv"], "name,source\na,40001");
        assert_eq!(options["label"], "@home");
        assert!(parse_options(&["points=@/no/such/file".to_string()]).is_err());
        // A password is text, from a file too, without its newline.
        let pw = dir.join("scada.pw");
        std::fs::write(&pw, "123456\n").unwrap();
        let options = parse_options(&[
            format!("password=@{}", pw.display()),
            "token=42".to_string(),
            "unit=3".to_string(),
        ])
        .unwrap();
        assert_eq!(options["password"], "123456");
        assert_eq!(options["token"], "42");
        assert_eq!(options["unit"], 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
