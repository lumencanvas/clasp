//! EDS and DCF files (CiA 306): a device's object dictionary as its maker
//! describes it, for the names, types and access of its objects.
//!
//! An EDS is an INI file. Each object is a section named by its index in
//! hex (`[6041]`), each subindex of an array or record one of its own
//! (`[6000sub1]`), with `ParameterName`, `ObjectType`, `DataType`,
//! `AccessType`, `DefaultValue` and `PDOMapping`.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::value::DataType;

/// The EDS files given: one for every node, and one for each node that
/// differs.
#[derive(Clone, Debug, Default)]
pub struct Files {
    pub every: Option<Arc<Dictionary>>,
    pub by_node: BTreeMap<u8, Arc<Dictionary>>,
}

impl Files {
    /// The dictionary of `node`: its own file, else the one for every node.
    pub fn of(&self, node: u8) -> Option<&Dictionary> {
        self.by_node
            .get(&node)
            .or(self.every.as_ref())
            .map(|d| &**d)
    }

    pub fn is_empty(&self) -> bool {
        self.every.is_none() && self.by_node.is_empty()
    }
}

/// One object, or one subindex of an array or record.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Its own name: an object's, or a subindex's.
    pub name: String,
    /// The array's or record's name, for a subindex of one.
    pub parent: Option<String>,
    /// Its type; none for a type the gateway does not read.
    pub data_type: Option<DataType>,
    pub read: bool,
    pub write: bool,
    /// Whether it may be mapped to a PDO.
    pub pdo: bool,
}

impl Entry {
    /// The name a point gives it: the subindex's with its parent's in
    /// front, else its own.
    pub fn full_name(&self) -> String {
        match &self.parent {
            Some(parent) => format!("{parent} {}", self.name),
            None => self.name.clone(),
        }
    }
}

/// The object dictionary an EDS describes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dictionary {
    pub vendor: Option<String>,
    pub product: Option<String>,
    pub entries: BTreeMap<(u16, u8), Entry>,
}

impl Dictionary {
    pub fn parse(text: &str) -> Result<Dictionary, String> {
        let mut sections: Vec<(String, BTreeMap<String, String>)> = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[') {
                let name = name
                    .strip_suffix(']')
                    .ok_or_else(|| format!("line {}: a section name without its ]", n + 1))?;
                sections.push((name.trim().to_ascii_lowercase(), BTreeMap::new()));
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if let Some((_, keys)) = sections.last_mut() {
                keys.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
            }
        }
        let mut dict = Dictionary::default();
        let object_type = |keys: &BTreeMap<String, String>| {
            keys.get("objecttype").and_then(|v| number(v)).unwrap_or(7)
        };
        // Arrays and records first: their subindexes have sections of
        // their own, which may come before them.
        let mut parents: BTreeMap<u16, String> = BTreeMap::new();
        for (name, keys) in &sections {
            if let Some((index, None)) = section_address(name) {
                if matches!(object_type(keys), 8 | 9) {
                    parents.insert(
                        index,
                        keys.get("parametername").cloned().unwrap_or_default(),
                    );
                }
            }
        }
        for (name, keys) in &sections {
            if name == "deviceinfo" {
                dict.vendor = keys.get("vendorname").filter(|v| !v.is_empty()).cloned();
                dict.product = keys.get("productname").filter(|v| !v.is_empty()).cloned();
            }
            let Some((index, sub)) = section_address(name) else {
                continue;
            };
            let parameter = keys.get("parametername").cloned().unwrap_or_default();
            match sub {
                None if object_type(keys) == 7 => {
                    dict.entries
                        .insert((index, 0), entry(parameter, None, keys));
                }
                None => {}
                Some(sub) => {
                    let parent = parents.get(&index).cloned();
                    dict.entries
                        .insert((index, sub), entry(parameter, parent, keys));
                }
            }
        }
        if dict.entries.is_empty() {
            return Err(
                "no objects: is it an EDS file? Its objects are sections such as [1000]".into(),
            );
        }
        Ok(dict)
    }

    /// The entry a name names: an object's own, or a subindex's with or
    /// without its parent's in front, case and separators aside.
    pub fn named(&self, name: &str) -> Result<Option<(u16, u8)>, String> {
        let wanted = normalize(name);
        let mut found: Vec<(u16, u8)> = self
            .entries
            .iter()
            .filter(|(_, e)| normalize(&e.full_name()) == wanted)
            .map(|(k, _)| *k)
            .collect();
        if found.is_empty() {
            found = self
                .entries
                .iter()
                .filter(|(_, e)| normalize(&e.name) == wanted)
                .map(|(k, _)| *k)
                .collect();
        }
        match found.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(*one)),
            many => Err(format!(
                "{name:?} names {} objects of the EDS file ({}): give the index",
                many.len(),
                many.iter()
                    .take(4)
                    .map(|(i, s)| format!("{i:04X}.{s}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}

fn entry(name: String, parent: Option<String>, keys: &BTreeMap<String, String>) -> Entry {
    let access = keys
        .get("accesstype")
        .map(|a| a.to_ascii_lowercase())
        .unwrap_or_else(|| "rw".into());
    let (read, write) = match access.as_str() {
        "ro" | "const" => (true, false),
        "wo" => (false, true),
        _ => (true, true),
    };
    Entry {
        name,
        parent,
        data_type: keys
            .get("datatype")
            .and_then(|v| number(v))
            .and_then(|code| DataType::from_code(code as u16)),
        read,
        write,
        pdo: keys.get("pdomapping").and_then(|v| number(v)).unwrap_or(0) != 0,
    }
}

/// `6041` is object 0x6041; `6000sub1` its subindex 1.
fn section_address(name: &str) -> Option<(u16, Option<u8>)> {
    let (index, sub) = match name.split_once("sub") {
        Some((i, s)) => (i, Some(s)),
        None => (name, None),
    };
    if index.is_empty() || index.len() > 4 || !index.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let index = u16::from_str_radix(index, 16).ok()?;
    let sub = match sub {
        Some(s) => Some(u8::from_str_radix(s, 16).ok()?),
        None => None,
    };
    Some((index, sub))
}

/// A number as an EDS writes one: `0x1A`, `012` (octal) or `26`.
fn number(text: &str) -> Option<u64> {
    let t = text.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).ok();
    }
    if t.len() > 1 && t.starts_with('0') && t.bytes().all(|b| b.is_ascii_digit()) {
        return u64::from_str_radix(&t[1..], 8).ok();
    }
    t.parse().ok()
}

/// A name with case and separators set aside.
pub fn normalize(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}
