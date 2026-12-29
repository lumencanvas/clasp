//! What a current or sample document says: the observations of each
//! data item, in sequence.

use roxmltree::Node;

use crate::error::Error;
use crate::model::Category;
use crate::xml;

/// A streams document's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Changes when the agent restarts: its sequence numbers start over.
    pub instance_id: u64,
    /// The sequence number to ask for next.
    pub next_sequence: u64,
    /// The oldest the agent still holds.
    pub first_sequence: u64,
    pub last_sequence: u64,
}

/// How a condition stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Level {
    Normal,
    Warning,
    Fault,
    Unavailable,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Normal => "NORMAL",
            Level::Warning => "WARNING",
            Level::Fault => "FAULT",
            Level::Unavailable => "UNAVAILABLE",
        }
    }
}

/// One condition: its level, and for a warning or fault the code and
/// text the controller gave.
#[derive(Clone, Debug, PartialEq)]
pub struct Condition {
    pub level: Level,
    pub native_code: Option<String>,
    pub native_severity: Option<String>,
    pub qualifier: Option<String>,
    pub text: Option<String>,
}

/// An observation's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// The agent does not know it: the machine or adapter is off.
    Unavailable,
    Number(f64),
    /// Several numbers: a 3D position, or a time series.
    Numbers(Vec<f64>),
    Text(String),
    /// A data set's or table's entries, by key. A table's cells are
    /// `key.cell`.
    Entries(Vec<(String, String)>),
    Condition(Condition),
}

/// One observation.
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    /// The device stream it came in, by name.
    pub device: String,
    pub data_item_id: String,
    pub name: Option<String>,
    pub category: Category,
    /// Its element, such as `Position`: the data item's type in camel case.
    pub element: String,
    pub sequence: u64,
    pub timestamp: String,
    pub sub_type: Option<String>,
    pub value: Value,
}

/// A current or sample document.
#[derive(Clone, Debug, PartialEq)]
pub struct Streams {
    pub header: Header,
    /// In sequence order.
    pub observations: Vec<Observation>,
}

/// Read a streams document.
pub fn parse_streams(text: &str) -> Result<Streams, Error> {
    let doc = xml::document(text, "MTConnectStreams")?;
    let root = doc.root_element();
    let h = xml::child(root, "Header")
        .ok_or_else(|| Error::Document("streams without a header".into()))?;
    let header = Header {
        instance_id: xml::number(h, "instanceId")?,
        next_sequence: xml::number(h, "nextSequence")?,
        first_sequence: xml::number(h, "firstSequence")?,
        last_sequence: xml::number(h, "lastSequence")?,
    };
    let mut observations = Vec::new();
    for device in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "DeviceStream")
    {
        let name = device.attribute("name").unwrap_or_default();
        for group in device.descendants().filter(Node::is_element) {
            let category = match group.tag_name().name() {
                "Samples" => Category::Sample,
                "Events" => Category::Event,
                "Condition" => Category::Condition,
                _ => continue,
            };
            for node in group.children().filter(Node::is_element) {
                if let Some(o) = observation(node, name, category) {
                    observations.push(o);
                }
            }
        }
    }
    observations.sort_by_key(|o| o.sequence);
    Ok(Streams {
        header,
        observations,
    })
}

fn observation(node: Node, device: &str, category: Category) -> Option<Observation> {
    let data_item_id = node.attribute("dataItemId")?.to_string();
    let element = node.tag_name().name().to_string();
    let text = node.text().unwrap_or_default().trim();
    let value = match category {
        Category::Condition => Value::Condition(Condition {
            level: match element.as_str() {
                "Normal" => Level::Normal,
                "Warning" => Level::Warning,
                "Fault" => Level::Fault,
                _ => Level::Unavailable,
            },
            native_code: node.attribute("nativeCode").map(str::to_string),
            native_severity: node.attribute("nativeSeverity").map(str::to_string),
            qualifier: node.attribute("qualifier").map(str::to_string),
            text: (!text.is_empty()).then(|| text.to_string()),
        }),
        _ if text == "UNAVAILABLE" => Value::Unavailable,
        _ if node
            .children()
            .any(|n| n.is_element() && n.tag_name().name() == "Entry") =>
        {
            Value::Entries(entries(node))
        }
        Category::Sample => numbers(text),
        Category::Event => Value::Text(text.to_string()),
    };
    Some(Observation {
        device: device.to_string(),
        data_item_id,
        name: node.attribute("name").map(str::to_string),
        category,
        element,
        sequence: node.attribute("sequence")?.parse().ok()?,
        timestamp: node.attribute("timestamp").unwrap_or_default().to_string(),
        sub_type: node.attribute("subType").map(str::to_string),
        value,
    })
}

/// A sample's text: a number, several, or text a sample should not have.
fn numbers(text: &str) -> Value {
    if let Ok(n) = text.parse::<f64>() {
        return Value::Number(n);
    }
    let parts: Result<Vec<f64>, _> = text.split_whitespace().map(str::parse).collect();
    match parts {
        Ok(parts) if !parts.is_empty() => Value::Numbers(parts),
        _ => Value::Text(text.to_string()),
    }
}

/// A data set's or table's entries.
fn entries(node: Node) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for entry in node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "Entry")
    {
        let key = entry.attribute("key").unwrap_or_default();
        let cells: Vec<Node> = entry
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "Cell")
            .collect();
        if cells.is_empty() {
            out.push((
                key.to_string(),
                entry.text().unwrap_or_default().trim().to_string(),
            ));
        }
        for cell in cells {
            out.push((
                format!("{key}.{}", cell.attribute("key").unwrap_or_default()),
                cell.text().unwrap_or_default().trim().to_string(),
            ));
        }
    }
    out
}
