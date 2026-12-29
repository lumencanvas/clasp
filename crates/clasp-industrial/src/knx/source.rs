//! A KNX point's source: a group address and the datapoint type its
//! values are, as ETS shows them: `1/2/3 9.001`, `1/2/3 DPST-9-1`, or a
//! two level `1/234` or free `4660` address.

use knust::protocol::address::RawGroupAddress;
use knust::protocol::dpt::DptType;
use std::fmt;

/// Where a KNX point is, and how its bytes are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub address: RawGroupAddress,
    /// None when the source names none: a bool point is then 1.001.
    pub dpt: Option<DptType>,
}

impl Source {
    pub fn parse(text: &str) -> Result<Source, String> {
        let mut parts = text.split_whitespace();
        let address = parts
            .next()
            .ok_or("give the group address, such as 1/2/3 9.001")?;
        let address = group_address(address)?;
        let dpt = parts.next().map(dpt).transpose()?;
        if let Some(extra) = parts.next() {
            return Err(format!("{extra:?} after the datapoint type"));
        }
        Ok(Source { address, dpt })
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.dpt {
            Some(dpt) => write!(f, "{} {}", self.address, dpt.number_str()),
            None => write!(f, "{}", self.address),
        }
    }
}

/// A group address in three levels (`1/2/3`), two (`1/234`) or as one
/// number (`4660`).
pub fn group_address(text: &str) -> Result<RawGroupAddress, String> {
    let bad = || format!("{text:?} is not a group address such as 1/2/3");
    let numbers = text
        .split('/')
        .map(|n| n.trim().parse::<u16>().map_err(|_| bad()))
        .collect::<Result<Vec<u16>, String>>()?;
    let raw = match numbers[..] {
        [main, middle, sub] => {
            if main > 31 || middle > 7 || sub > 255 {
                return Err(format!(
                    "{text}: a main group is 0 to 31, a middle group 0 to 7 and a sub group 0 to 255"
                ));
            }
            (main << 11) | (middle << 8) | sub
        }
        [main, sub] => {
            if main > 31 || sub > 2047 {
                return Err(format!(
                    "{text}: in two levels a main group is 0 to 31 and the rest 0 to 2047"
                ));
            }
            (main << 11) | sub
        }
        [raw] => raw,
        _ => return Err(bad()),
    };
    if raw == 0 {
        return Err("0/0/0 is the broadcast address, not a group".into());
    }
    RawGroupAddress::try_new(
        (raw >> 11) as u8,
        ((raw >> 8) & 7) as u8,
        (raw & 0xFF) as u8,
    )
    .map_err(|e| format!("{text}: {e}"))
}

/// A datapoint type: `9.001`, `DPST-9-1`, `DPT-9` (its first sub type),
/// `dpt9.001`.
pub fn dpt(text: &str) -> Result<DptType, String> {
    let bad = || format!("{text:?} is not a KNX datapoint type such as 9.001 or DPST-9-1");
    let t = text.trim().to_ascii_uppercase();
    let (main, sub) = if let Some(rest) = t.strip_prefix("DPST-") {
        let (main, sub) = rest.split_once('-').ok_or_else(bad)?;
        (main.to_string(), Some(sub.to_string()))
    } else if let Some(rest) = t.strip_prefix("DPT-") {
        (rest.to_string(), None)
    } else {
        let rest = t.strip_prefix("DPT").unwrap_or(&t);
        match rest.split_once('.') {
            Some((main, sub)) => (main.to_string(), Some(sub.to_string())),
            None => (rest.to_string(), None),
        }
    };
    let main: u16 = main.parse().map_err(|_| bad())?;
    let found = match sub {
        Some(sub) => DptType::from_number(main, sub.parse().map_err(|_| bad())?),
        // A main type alone: its lowest sub type.
        None => (0..1000).find_map(|sub| DptType::from_number(main, sub)),
    };
    found.ok_or_else(|| format!("{text}: datapoint type not known"))
}
