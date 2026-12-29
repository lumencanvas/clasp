//! How the gateway opens its association with the IED: the ACSE password
//! and the OSI selectors, AP title and AE qualifier the IED is addressed
//! by, as its SCL file's `Communication` section gives them.

use iec61850_kit::model::OsiAddress;
use iec61850_kit::proto::mms::association::AssociationConfig;

/// The IED's addressing, where it is not the usual.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Addressing {
    /// The ACSE password, for an IED that asks for one.
    pub password: Option<String>,
    pub tsel: Option<Vec<u8>>,
    pub ssel: Option<Vec<u8>>,
    pub psel: Option<Vec<u8>>,
    pub ap_title: Option<Vec<u32>>,
    pub ae_qualifier: Option<i64>,
}

impl Addressing {
    /// Read the addressing options in `options`; an empty one is not given.
    pub fn from_options(options: &serde_json::Value) -> Result<Addressing, String> {
        let text = |key: &str| -> Result<Option<String>, String> {
            match options.get(key) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::String(s)) if s.trim().is_empty() => Ok(None),
                Some(serde_json::Value::String(s)) => Ok(Some(s.clone())),
                Some(serde_json::Value::Number(n)) => Ok(Some(n.to_string())),
                Some(_) => Err(format!("{key} is text")),
            }
        };
        let password = text("password")?;
        if password.as_ref().is_some_and(|p| p.len() > 255) {
            return Err("password is at most 255 characters".into());
        }
        Ok(Addressing {
            password,
            tsel: text("tsel")?.map(|t| selector("tsel", &t)).transpose()?,
            ssel: text("ssel")?.map(|t| selector("ssel", &t)).transpose()?,
            psel: text("psel")?.map(|t| selector("psel", &t)).transpose()?,
            ap_title: text("ap_title")?.map(|t| ap_title(&t)).transpose()?,
            ae_qualifier: text("ae_qualifier")?
                .map(|t| {
                    t.trim()
                        .parse::<i64>()
                        .map_err(|_| format!("ae_qualifier {t:?} is a whole number, such as 12"))
                })
                .transpose()?,
        })
    }

    /// Put this addressing on the association `config` opens.
    pub fn apply(&self, config: &mut AssociationConfig) {
        if let Some(p) = &self.password {
            config.password = Some(p.clone());
        }
        let remote = &mut config.remote;
        if let Some(t) = &self.tsel {
            remote.t_sel = t.clone();
        }
        if let Some(s) = &self.ssel {
            remote.s_sel = s.clone();
        }
        if let Some(p) = &self.psel {
            remote.p_sel = p.clone();
        }
        if let Some(a) = &self.ap_title {
            remote.ap_title = Some(a.clone());
        }
        if let Some(q) = self.ae_qualifier {
            remote.ae_qualifier = Some(q);
        }
    }
}

/// The addressing options an SCL file's address gives, as option text,
/// for those `options` does not give itself.
pub fn from_scl(address: &OsiAddress, options: &mut serde_json::Map<String, serde_json::Value>) {
    let mut put = |key: &str, value: Option<String>| {
        let given = options
            .get(key)
            .is_some_and(|v| !v.is_null() && v.as_str() != Some(""));
        if let (false, Some(value)) = (given, value) {
            options.insert(key.into(), value.into());
        }
    };
    put("tsel", address.t_sel.as_deref().map(hex));
    put("ssel", address.s_sel.as_deref().map(hex));
    put("psel", address.p_sel.as_deref().map(hex));
    put(
        "ap_title",
        address.ap_title.as_ref().map(|arcs| {
            arcs.iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(".")
        }),
    );
    put("ae_qualifier", address.ae_qualifier.map(|q| q.to_string()));
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// A selector as hex, `0001` or `00 00 00 01`.
fn selector(key: &str, text: &str) -> Result<Vec<u8>, String> {
    let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let digits = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
        .unwrap_or(&digits);
    let wrong = || format!("{key} {text:?} is hex, such as 0001, of 1 to 16 bytes");
    if digits.is_empty() || digits.len() % 2 != 0 || digits.len() > 32 {
        return Err(wrong());
    }
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).map_err(|_| wrong()))
        .collect()
}

/// An AP title as its arcs, `1.1.1.999.1`.
fn ap_title(text: &str) -> Result<Vec<u32>, String> {
    let wrong = || format!("ap_title {text:?} is numbers with dots, such as 1.1.1.999.1");
    let arcs = text
        .trim()
        .split(['.', ','])
        .map(|a| a.trim().parse::<u32>().map_err(|_| wrong()))
        .collect::<Result<Vec<_>, _>>()?;
    if arcs.len() < 2 || arcs[0] > 2 || (arcs[0] < 2 && arcs[1] > 39) {
        return Err(wrong());
    }
    Ok(arcs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_usual_addressing_unless_said() {
        let none = Addressing::from_options(&json!({"tsel": "", "password": null})).unwrap();
        assert_eq!(none, Addressing::default());
        let mut config = AssociationConfig::default();
        let before = config.clone();
        none.apply(&mut config);
        assert_eq!(config, before);

        let given = Addressing::from_options(&json!({
            "password": "s3cret",
            "tsel": "0001",
            "ssel": "00 01",
            "psel": "0x00000001",
            "ap_title": "1.1.1.999.1",
            "ae_qualifier": 12,
        }))
        .unwrap();
        given.apply(&mut config);
        assert_eq!(config.password.as_deref(), Some("s3cret"));
        assert_eq!(config.remote.t_sel, [0, 1]);
        assert_eq!(config.remote.s_sel, [0, 1]);
        assert_eq!(config.remote.p_sel, [0, 0, 0, 1]);
        assert_eq!(config.remote.ap_title, Some(vec![1, 1, 1, 999, 1]));
        assert_eq!(config.remote.ae_qualifier, Some(12));
        // Only the IED's side: this end keeps its own.
        assert_eq!(config.local, before.local);
    }

    #[test]
    fn wrong_addressing_says_what_it_should_be() {
        for (options, says) in [
            (json!({"tsel": "001"}), "tsel"),
            (json!({"psel": "zz"}), "psel"),
            (json!({"ssel": "00".repeat(17)}), "1 to 16 bytes"),
            (json!({"ap_title": "1"}), "ap_title"),
            (json!({"ap_title": "3.1"}), "ap_title"),
            (json!({"ap_title": "1.x"}), "ap_title"),
            (json!({"ae_qualifier": "twelve"}), "ae_qualifier"),
            (json!({"tsel": true}), "tsel is text"),
        ] {
            let e = Addressing::from_options(&options).unwrap_err();
            assert!(e.contains(says), "{options}: {e}");
        }
    }

    #[test]
    fn an_scl_address_fills_what_is_not_given() {
        let address = OsiAddress {
            ip: Some("10.0.0.31".into()),
            t_sel: Some(vec![0, 1]),
            s_sel: Some(vec![0, 1]),
            p_sel: Some(vec![0, 0, 0, 1]),
            ap_title: Some(vec![1, 3, 9999, 33]),
            ae_qualifier: Some(33),
        };
        let mut options = json!({"psel": "00000002", "tsel": ""});
        from_scl(&address, options.as_object_mut().unwrap());
        assert_eq!(
            options,
            json!({
                "tsel": "0001",
                "ssel": "0001",
                "psel": "00000002",
                "ap_title": "1.3.9999.33",
                "ae_qualifier": "33",
            })
        );
        Addressing::from_options(&options).unwrap();
    }
}
