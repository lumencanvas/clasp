//! A point's source on a TwinCAT PLC: a symbol's name, or an index group
//! and offset.

use std::fmt;

/// Where a point's value is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A symbol, as TwinCAT names it: `MAIN.fTemp`, `GVL.aSpeeds[3]`,
    /// `MAIN.stMotor.fAmps`. TwinCAT finds it whatever its case.
    Symbol(String),
    /// Bytes at an index group and offset, such as `0x4020:10` for `%MB10`
    /// on TwinCAT 2. The point's type says how many.
    Raw { group: u32, offset: u32 },
}

impl Source {
    /// Read a source as a point gives it.
    pub fn parse(text: &str) -> Result<Source, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("give a symbol's name, as MAIN.fTemp".into());
        }
        if let Some((group, offset)) = text.split_once(':') {
            if starts_numeric(group) {
                let group = number(group).ok_or_else(|| {
                    format!("{text:?}: the index group {group:?} is not a number")
                })?;
                let offset = number(offset).ok_or_else(|| {
                    format!("{text:?}: the index offset {offset:?} is not a number")
                })?;
                return Ok(Source::Raw { group, offset });
            }
        }
        if text.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return Err(format!(
                "{text:?} is not a symbol's name; a location is group:offset, as 0x4020:10"
            ));
        }
        if let Some(bad) = text
            .chars()
            .find(|c| !(c.is_ascii_alphanumeric() || "_.[],".contains(*c)))
        {
            return Err(format!(
                "{text:?}: {bad:?} is not in a TwinCAT symbol's name"
            ));
        }
        let mut depth = 0i32;
        for c in text.chars() {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
            if !(0..=1).contains(&depth) {
                return Err(format!("{text:?}: its brackets do not match"));
            }
        }
        if depth != 0 || text.ends_with('.') || text.contains("..") {
            return Err(format!("{text:?} is not a whole symbol's name"));
        }
        Ok(Source::Symbol(text.to_string()))
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::Symbol(name) => f.write_str(name),
            Source::Raw { group, offset } => write!(f, "0x{group:X}:{offset}"),
        }
    }
}

fn starts_numeric(text: &str) -> bool {
    text.trim()
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit())
}

/// A number as TwinCAT tools write it: `0x4020`, `16#4020`, or decimal.
fn number(text: &str) -> Option<u32> {
    let text = text.trim().replace('_', "");
    let lower = text.to_ascii_lowercase();
    if let Some(hex) = lower
        .strip_prefix("0x")
        .or_else(|| lower.strip_prefix("16#"))
    {
        return u32::from_str_radix(hex, 16).ok();
    }
    lower.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_symbol_or_a_location() {
        assert_eq!(
            Source::parse(" MAIN.fTemp "),
            Ok(Source::Symbol("MAIN.fTemp".into()))
        );
        for name in [
            "GVL.aSpeeds[3]",
            "MAIN.stMotor.fAmps",
            "MAIN.aGrid[1,2]",
            ".gVar",
        ] {
            assert_eq!(Source::parse(name), Ok(Source::Symbol(name.into())));
        }
        assert_eq!(
            Source::parse("0x4020:10"),
            Ok(Source::Raw {
                group: 0x4020,
                offset: 10
            })
        );
        assert_eq!(
            Source::parse("16#F030:0x1_0"),
            Ok(Source::Raw {
                group: 0xF030,
                offset: 16
            })
        );
        assert_eq!(
            Source::Raw {
                group: 0x4020,
                offset: 10
            }
            .to_string(),
            "0x4020:10"
        );
    }

    #[test]
    fn what_is_not_a_source_says_why() {
        for (bad, says) in [
            ("", "give a symbol"),
            ("MAIN.f Temp", "not in a TwinCAT symbol"),
            ("MAIN.a[3", "not a whole"),
            ("MAIN.a]3[", "brackets do not match"),
            ("MAIN.a[[1]]", "brackets do not match"),
            ("MAIN.", "not a whole"),
            ("MAIN..x", "not a whole"),
            ("0x4020:ten", "offset"),
            ("4020", "group:offset"),
            ("%MW10", "not in a TwinCAT symbol"),
        ] {
            let e = Source::parse(bad).unwrap_err();
            assert!(e.contains(says), "{bad:?}: {e}");
        }
    }
}
